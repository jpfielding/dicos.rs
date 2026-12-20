#![cfg(feature = "jpeg-xl-encode")]

use dicos::{
    encode_jpeg_xl_cmyk, encode_jpeg_xl_cmyk_with_convention,
    img::Image,
    JpegXlDecoder,
    JpegXlInkConvention::{Amount, Inverted},
    JpegXlPerceptual,
};

#[test]
#[ignore = "requires libjxl cmyk_layers profile"]
fn equivalent_ink_conventions_across_precisions() {
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap());
    let file = std::fs::read(root.join("jxl/cmyk_layers.jxl")).unwrap();
    let original = JpegXlDecoder::new(&file).unwrap();
    let profile = original.original_icc().unwrap();
    let encoder = JpegXlPerceptual::new(95).unwrap();
    for bits in [8, 10, 12, 16] {
        let max = u16::MAX >> (16 - bits);
        let image =
            Image::from_data(17, 5, (0..85).map(|i| [0, max, i, max - i]).collect()).unwrap();
        let inverted = Image::from_data(
            17,
            5,
            image.data().iter().map(|p| p.map(|v| max - v)).collect(),
        )
        .unwrap();

        let lossless = encode_jpeg_xl_cmyk(&image, bits, profile).unwrap();
        assert!(
            lossless == encode_jpeg_xl_cmyk_with_convention(&image, bits, profile, Amount).unwrap()
        );
        assert!(
            lossless
                == encode_jpeg_xl_cmyk_with_convention(&inverted, bits, profile, Inverted).unwrap()
        );
        let decoder = JpegXlDecoder::new_checked(&lossless).unwrap();
        let planes = decoder.planar_frame(0).unwrap();
        assert_eq!(planes.len(), 4);
        for (c, plane) in planes.iter().enumerate() {
            assert_eq!(plane.data().len(), inverted.data().len());
            for (sample, pixel) in plane.data().iter().zip(inverted.data()) {
                assert_eq!(
                    (sample * f32::from(max)).round() as u16,
                    pixel[c],
                    "{bits}-bit channel {c}"
                );
            }
        }

        let lossy = encoder.encode_cmyk(&image, bits, profile).unwrap();
        assert!(
            lossy
                == encoder
                    .encode_cmyk_with_convention(&image, bits, profile, Amount)
                    .unwrap()
        );
        assert!(
            lossy
                == encoder
                    .encode_cmyk_with_convention(&inverted, bits, profile, Inverted)
                    .unwrap()
        );
    }
}
