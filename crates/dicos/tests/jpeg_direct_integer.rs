#![cfg(feature = "jpeg-extended")]

use dicos::{
    img::Image,
    jpeg_extended::{read_coefficients, CmykColor, Color, ComponentQuantization, DctOptions},
    transfer::JPEG_EXTENDED,
};

// A distinct slot for each component selects the direct coefficient writer.
// Copy the backend's actual quantizers to isolate rounding and edge padding.
fn compare(
    options: &DctOptions,
    layout: impl std::fmt::Debug,
    encode: impl Fn(&DctOptions) -> Vec<u8>,
) {
    let expected = read_coefficients(&encode(options)).unwrap();
    let mut direct = options.clone();
    direct.component_quantization = Some(ComponentQuantization {
        tables: expected.iter().map(|p| p.quantization).collect(),
        slots: (0..expected.len() as u8).collect(),
    });
    let actual = read_coefficients(&encode(&direct)).unwrap();
    assert_eq!(actual.len(), expected.len());
    for (a, e) in actual.iter().zip(expected) {
        assert_eq!((a.id, a.width, a.height), (e.id, e.width, e.height));
        assert_eq!(a.quantization, e.quantization);
        assert_eq!(a.blocks.len(), e.blocks.len());
        for (i, (block, reference)) in a.blocks.iter().zip(e.blocks).enumerate() {
            assert_eq!(
                *block, reference,
                "{layout:?}, {} bits, smoothing {}, component {}, block {i}",
                options.precision, options.smoothing, a.id
            );
        }
    }
}

#[test]
fn direct_integer_matches_backend_across_component_layouts() {
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let values = (0..29 * 17u32)
            .map(|i| [37, 103, 541, 853].map(|k| ((i * i * 13 + i * k + 19) as u16) & max));
        let gray = Image::from_data(29, 17, values.clone().map(|p| p[0]).collect()).unwrap();
        let pair =
            Image::from_data(29, 17, values.clone().map(|[a, b, _, _]| [a, b]).collect()).unwrap();
        let rgb = Image::from_data(
            29,
            17,
            values.clone().map(|[a, b, c, _]| [a, b, c]).collect(),
        )
        .unwrap();
        let inks = Image::from_data(29, 17, values.collect()).unwrap();
        for smoothing in [0, 49, 100] {
            let mut opts = DctOptions::new(bits, 93);
            opts.smoothing = smoothing;
            compare(&opts, "gray", |o| {
                o.encode_gray(&gray, JPEG_EXTENDED).unwrap()
            });
            compare(&opts, "pair", |o| {
                o.encode_pair(&pair, JPEG_EXTENDED).unwrap()
            });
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
                compare(&opts, color, |o| {
                    o.encode_rgb(&rgb, JPEG_EXTENDED, color).unwrap()
                });
            }
            for color in [
                CmykColor::Cmyk,
                CmykColor::Ycck444,
                CmykColor::Ycck422,
                CmykColor::Ycck420,
                CmykColor::Ycck440,
                CmykColor::Ycck411,
                CmykColor::Ycck441,
            ] {
                compare(&opts, color, |o| {
                    o.encode_cmyk(&inks, JPEG_EXTENDED, color).unwrap()
                });
            }
        }
    }
}
